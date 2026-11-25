// Fake Anthropic Messages API for the Ask Hearth e2e.
// Replays one scripted chat: a read-only tool, a confirmation, a decline, then an approve.
// Never calls the real API and never accepts a real key as anything but a header check.
// Usage: node mock-anthropic.mjs [port]
import http from "node:http";
import { anthropicPort } from "./ports.mjs";

const port = Number(process.argv[2] ?? anthropicPort);
const origin = `http://127.0.0.1:${port}`;
let installCount = 0;
let last = null;
let lastChat = null;
let chatCallCount = 0;
let chatModId = null;

function ev(event, data) {
  return `event: ${event}\ndata: ${JSON.stringify(data)}\n\n`;
}

function messageStart() {
  return ev("message_start", {
    type: "message_start",
    message: {
      id: "msg_e2e",
      type: "message",
      role: "assistant",
      content: [],
      model: "claude-opus-5-5",
      stop_reason: null,
      usage: { input_tokens: 20, output_tokens: 1, cache_read_input_tokens: 9, cache_creation_input_tokens: 2 },
    },
  });
}

function textTurn(text) {
  return (
    messageStart() +
    ev("content_block_start", { type: "content_block_start", index: 0, content_block: { type: "text", text: "" } }) +
    ev("content_block_delta", { type: "content_block_delta", index: 0, delta: { type: "text_delta", text } }) +
    ev("content_block_stop", { type: "content_block_stop", index: 0 }) +
    ev("message_delta", { type: "message_delta", delta: { stop_reason: "end_turn", stop_sequence: null }, usage: { output_tokens: 8 } }) +
    ev("message_stop", { type: "message_stop" })
  );
}

function listTurn() {
  return (
    messageStart() +
    ev("content_block_start", { type: "content_block_start", index: 0, content_block: { type: "thinking", thinking: "", signature: "" } }) +
    ev("content_block_delta", { type: "content_block_delta", index: 0, delta: { type: "thinking_delta", thinking: "Looking at the installed mods before answering." } }) +
    ev("content_block_delta", { type: "content_block_delta", index: 0, delta: { type: "signature_delta", signature: "sig-e2e-list-01" } }) +
    ev("content_block_stop", { type: "content_block_stop", index: 0 }) +
    ev("content_block_start", { type: "content_block_start", index: 1, content_block: { type: "tool_use", id: "toolu_list", name: "list_mods", input: {} } }) +
    ev("content_block_delta", { type: "content_block_delta", index: 1, delta: { type: "input_json_delta", partial_json: "{}" } }) +
    ev("content_block_stop", { type: "content_block_stop", index: 1 }) +
    ev("ping", { type: "ping" }) +
    ev("message_delta", { type: "message_delta", delta: { stop_reason: "tool_use", stop_sequence: null }, usage: { output_tokens: 12 } }) +
    ev("message_stop", { type: "message_stop" })
  );
}

function installTurn() {
  installCount += 1;
  const input = JSON.stringify({ mod_id: 1234, file_id: 11, name: "Better Armor", version: "1.2" });
  return (
    messageStart() +
    ev("content_block_start", {
      type: "content_block_start",
      index: 0,
      content_block: { type: "tool_use", id: `toolu_install_${installCount}`, name: "install_nexus_file", input: {} },
    }) +
    ev("content_block_delta", { type: "content_block_delta", index: 0, delta: { type: "input_json_delta", partial_json: input } }) +
    ev("content_block_stop", { type: "content_block_stop", index: 0 }) +
    ev("message_delta", { type: "message_delta", delta: { stop_reason: "tool_use", stop_sequence: null }, usage: { output_tokens: 16 } }) +
    ev("message_stop", { type: "message_stop" })
  );
}

function answerTurn(modId) {
  const text = `Better Armor is already in the load.\n\n1. Open [[mod:${modId}|Better Armor]] and leave it enabled.\n2. If the main menu still crashes, install the Nexus update below.`;
  const input = JSON.stringify({ mod_id: 1234, file_id: 11, name: "Better Armor", version: "1.2" });
  installCount += 1;
  return (
    messageStart() +
    ev("content_block_start", { type: "content_block_start", index: 0, content_block: { type: "text", text: "" } }) +
    ev("content_block_delta", { type: "content_block_delta", index: 0, delta: { type: "text_delta", text } }) +
    ev("content_block_stop", { type: "content_block_stop", index: 0 }) +
    ev("content_block_start", {
      type: "content_block_start",
      index: 1,
      content_block: { type: "tool_use", id: `toolu_install_${installCount}`, name: "install_nexus_file", input: {} },
    }) +
    ev("content_block_delta", { type: "content_block_delta", index: 1, delta: { type: "input_json_delta", partial_json: input } }) +
    ev("content_block_stop", { type: "content_block_stop", index: 1 }) +
    ev("message_delta", { type: "message_delta", delta: { stop_reason: "tool_use", stop_sequence: null }, usage: { output_tokens: 20 } }) +
    ev("message_stop", { type: "message_stop" })
  );
}

function modIdFrom(parsed) {
  const armor = Array.isArray(parsed?.mods) ? parsed.mods.find((mod) => mod.name === "Better Armor") : null;
  return armor?.id ?? parsed?.mods?.[0]?.id ?? 1;
}

function replyFor(messages) {
  const user = [...(messages ?? [])].reverse().find((message) => message.role === "user");
  const content = user?.content;
  if (typeof content === "string") {
    return /please install/i.test(content) ? installTurn() : listTurn();
  }
  if (!Array.isArray(content)) return textTurn("I need a bit more to go on.");
  for (const block of content) {
    if (block?.type !== "tool_result" || typeof block.content !== "string") continue;
    if (block.content.includes("The user declined.")) return textTurn("Okay, leaving that mod alone.");
    try {
      const parsed = JSON.parse(block.content);
      if (parsed?.started === true) return textTurn("Download started.");
      if (Array.isArray(parsed?.mods)) return answerTurn(modIdFrom(parsed));
    } catch {
      /* not JSON */
    }
  }
  return textTurn("I couldn't read that tool result.");
}

function record(req, body) {
  const key = req.headers["x-api-key"] ?? "";
  const tools = Array.isArray(body.tools) ? body.tools.map((tool) => tool.name) : [];
  last = {
    path: req.url,
    headers: {
      anthropicVersion: req.headers["anthropic-version"] ?? null,
      anthropicBeta: req.headers["anthropic-beta"] ?? null,
      contentType: req.headers["content-type"] ?? null,
      keyLooksPlausible: typeof key === "string" && key.startsWith("sk-ant-") && key.length >= 20,
    },
    body: {
      model: body.model ?? null,
      max_tokens: body.max_tokens ?? null,
      stream: body.stream ?? null,
      thinking: body.thinking ?? null,
      output_config: body.output_config ?? null,
      cache_control: body.cache_control ?? null,
      fallbacks: body.fallbacks ?? null,
      temperature: Object.prototype.hasOwnProperty.call(body, "temperature"),
      top_p: Object.prototype.hasOwnProperty.call(body, "top_p"),
      top_k: Object.prototype.hasOwnProperty.call(body, "top_k"),
      tool_choice: Object.prototype.hasOwnProperty.call(body, "tool_choice"),
      tools,
      systemHasHardlink: typeof body.system === "string" && body.system.includes("hardlink"),
      systemHasGame: typeof body.system === "string" && body.system.includes("Skyrim"),
      signatureEchoed: JSON.stringify(body.messages ?? []).includes("sig-e2e-list-01"),
    },
  };
}

function chatTurn(messages) {
  const message = messages?.at(-1);
  const frames = [];
  const emit = (delta, finish_reason = null) =>
    frames.push({ choices: [{ index: 0, delta, finish_reason }] });
  function tool(name, args) {
    const id = "call_fixture_" + ++chatCallCount;
    const input = JSON.stringify(args);
    const split = Math.max(1, Math.floor(input.length / 2));
    emit({ tool_calls: [{ index: 0, id, type: "function", function: { name, arguments: input.slice(0, split) } }] });
    emit({ tool_calls: [{ index: 0, function: { arguments: input.slice(split) } }] });
    emit({}, "tool_calls");
  }
  if (message?.role === "user") {
    if (chatModId && /disable/i.test(message.content)) {
      tool("set_mod_enabled", { mod_id: chatModId, enabled: false });
    } else {
      tool("list_mods", {});
    }
  } else if (message?.role === "tool") {
    if (message.content.includes("The user declined.")) {
      emit({ content: "The mod is still enabled." }, "stop");
    } else {
      const result = JSON.parse(message.content);
      if (Array.isArray(result.mods)) {
        chatModId = modIdFrom(result);
        emit({ content: "I found Better Armor." });
        tool("set_mod_enabled", { mod_id: chatModId, enabled: false });
      } else {
        emit({ content: result.enabled === false ? "The mod is now disabled." : "Unexpected tool result." }, "stop");
      }
    }
  }
  return frames.map((frame) => ev("message", frame)).join("") + "data: [DONE]\n\n";
}

const server = http.createServer((req, res) => {
  const url = new URL(req.url ?? "/", origin);
  if (req.method === "GET" && url.pathname === "/__last") {
    res.writeHead(200, { "content-type": "application/json" });
    res.end(JSON.stringify(last));
    return;
  }
  if (req.method === "GET" && url.pathname === "/v1/models") {
    res.writeHead(200, { "content-type": "application/json" });
    res.end(JSON.stringify({ data: [{ id: "hearth-fixture-model" }] }));
    return;
  }
  if (req.method === "GET" && url.pathname === "/__last_chat") {
    res.writeHead(200, { "content-type": "application/json" });
    res.end(JSON.stringify(lastChat));
    return;
  }
  const compatible = url.pathname === "/v1/chat/completions";
  if (req.method !== "POST" || (url.pathname !== "/v1/messages" && !compatible)) {
    res.writeHead(404, { "content-type": "application/json" });
    res.end(JSON.stringify({ error: "not found" }));
    return;
  }
  let raw = "";
  req.on("data", (chunk) => {
    raw += chunk;
  });
  req.on("end", () => {
    let body = {};
    try {
      body = JSON.parse(raw || "{}");
    } catch {
      res.writeHead(400, { "content-type": "application/json" });
      res.end(JSON.stringify({ error: "bad json" }));
      return;
    }
    if (compatible) {
      lastChat = {
        model: body.model,
        hasFixtureAuth: req.headers.authorization === "Bearer sk-e2e-openai-fixture-0123456789",
        stream: body.stream,
        tools: body.tools?.map((tool) => tool.function?.name),
      };
    } else {
      record(req, body);
    }
    const sse = compatible ? chatTurn(body.messages) : replyFor(body.messages);
    console.log(compatible ? "chat completions turn" : "anthropic turn", body.messages?.length ?? 0, "bytes", sse.length);
    res.writeHead(200, { "content-type": "text/event-stream", "cache-control": "no-cache" });
    res.end(sse);
  });
});

server.listen(port, "127.0.0.1", () => {
  console.log(`mock anthropic on ${origin}`);
});
