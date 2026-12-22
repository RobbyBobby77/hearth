// Fake AI services for the Ask Hearth suite. mock-nexus.mjs serves them under
// /ai/<service>, so a test run needs no keys and no internet.
//
// The "model" is a script: what it says depends on the player's question and
// on what its tools returned since. It answers in each of the three request
// formats Hearth speaks, and refuses a chat the real services would refuse.

export const keys = {
  anthropic: "sk-ant-e2e-fixture-0123456789",
  openai: "sk-proj-e2e-fixture-0123456789",
};
const lists = {
  anthropic: [
    { id: "claude-haiku-5-5", display_name: "Claude Haiku 5.5" },
    { id: "claude-opus-5-6", display_name: "Claude Opus 5.6" },
  ],
  openai: [
    { id: "gpt-6-luna", created: 1 },
    { id: "gpt-6.2-sol", created: 2 },
    { id: "text-embedding-3-large", created: 3 },
  ],
  ollama: [{ id: "qwen3.5:9b" }],
};

/** Every request so far, for the suite to look at. */
const log = [];
/** Answers the next requests get instead of the script's. */
let failures = [];
let answers = 0;

// ---- the script ------------------------------------------------------------

/** `results` are what the tools returned since the question, oldest first. */
function think(asked, results) {
  const question = asked.split("\n\n").at(-1);
  const latest = (name) => results.filter((result) => result.name === name).at(-1);
  if (/example quest/i.test(question)) return setUpGame(latest);
  if (/lanterns/i.test(question)) return { text: "They light the way." };
  if (/take your time/i.test(question)) return { text: "First I look at every single mod, and then", hold: true };
  if (/better armor/i.test(question)) return changeMod(latest);
  return { text: `You asked: ${question}` };
}

function setUpGame(latest) {
  const setup = {
    game: latest("find_games")?.value.games?.[0]?.game,
    mod: latest("choose_mod_file")?.value.mod,
    name: "Example Quest",
    program: "ExampleQuest.exe",
    why: "The game runs on Unity, and the mod is a BepInEx plugin.",
  };
  const { game, mod } = setup;
  const suggested = latest("propose_game_setup");
  if (!latest("read_skill")) return { thinking: "Hearth has a guide for this.", calls: [["read_skill", { name: "game-setup" }]] };
  if (!latest("find_games")) return { calls: [["find_games", { name: "Example Quest" }]] };
  if (!latest("look_in_game_folder")) return { calls: [["look_in_game_folder", { game }]] };
  if (!latest("choose_mod_file")) {
    return {
      text: "I found **Example Quest**. It runs on Unity, so I need to see how its mods are made.",
      calls: [["choose_mod_file", { why: "Pick any normal mod for Example Quest, not a mod loader." }]],
    };
  }
  if (!latest("read_mod_text")) return { calls: [["look_in_mod_file", { mod }], ["read_mod_text", { mod, file: "README.txt" }]] };
  // Wrong on purpose: Hearth has to notice before the player sees it.
  if (!suggested) return { calls: [["propose_game_setup", { ...setup, layout: "mods_folder", mods_folder: "Mods" }]] };
  if (suggested.problem) return { calls: [["propose_game_setup", { ...setup, layout: "bepinex" }]] };
  if (suggested.value.saved) return { text: "Example Quest is set up.\n\n1. Open it with the button above.\n2. Install BepInEx 5 (64-bit) first." };
  return { text: "Okay, I left it as it was. What looked wrong?" };
}

function changeMod(latest) {
  const change = latest("set_mod_enabled");
  const armor = latest("list_mods")?.value.mods?.find((mod) => mod.name === "Better Armor");
  if (!armor) return { thinking: "I should look at the installed mods first.", calls: [["list_mods", {}]] };
  if (!change) {
    return {
      text: `[[mod:${armor.id}|Better Armor]] replaces a texture the game came with.`,
      calls: [["set_mod_enabled", { mod_id: armor.id, enabled: !armor.enabled }]],
    };
  }
  if (change.value.done) return { text: change.value.enabled ? "Better Armor is on again." : "Better Armor is off now. Try the game." };
  return { text: "Okay, I left Better Armor alone." };
}

// ---- reading a chat ----------------------------------------------------------

class Refused extends Error {}

/** A tool result as the script sees it: `{ name, value }` or `{ name, problem }`. */
function readResult(name, content, failed) {
  let value = {};
  try {
    value = JSON.parse(content);
  } catch {
    if (failed) return { name, value: {}, problem: content };
  }
  if (typeof value !== "object" || value === null) value = {};
  return failed || value.is_error ? { name, value: {}, problem: value.error ?? content } : { name, value };
}

/** Each format's chat as the same list of steps. */
const readers = {
  messages(body) {
    const steps = [];
    for (const { role, content } of body.messages) {
      if (typeof content === "string") {
        steps.push(role === "user" ? { asked: content } : { said: content });
        continue;
      }
      for (const block of content) {
        if (block.type === "text") steps.push(role === "user" ? { asked: block.text } : { said: block.text });
        else if (block.type === "thinking" && signed.get(block.signature) !== block.thinking) throw new Refused("thinking blocks cannot be modified");
        else if (block.type === "tool_use") steps.push({ call: block.id, name: block.name });
        else if (block.type === "tool_result") steps.push({ result: block.tool_use_id, content: block.content, failed: block.is_error });
      }
    }
    return steps;
  },
  responses(body) {
    return body.input.flatMap((item) => {
      if (item.type === "function_call") return [{ call: item.call_id, name: item.name }];
      if (item.type === "function_call_output") return [{ result: item.call_id, content: item.output }];
      if (item.type === "reasoning") {
        if (!item.encrypted_content) throw new Refused("reasoning without its contents");
        return [];
      }
      if (item.role === "user") return [{ asked: item.content }];
      return [{ said: typeof item.content === "string" ? item.content : item.content[0].text }];
    });
  },
  chat(body) {
    return body.messages.flatMap((message) => {
      if (message.role === "user") return [{ asked: message.content }];
      if (message.role === "tool") return [{ result: message.tool_call_id, content: message.content }];
      if (message.role !== "assistant") return [];
      const calls = (message.tool_calls ?? []).map((call) => ({ call: call.id, name: call.function.name }));
      return message.content ? [{ said: message.content }, ...calls] : calls;
    });
  },
};
/** The thinking that goes with each signature this service gave out. */
const signed = new Map();

/** What the script needs. Every call must have its result right after it. */
function readChat(steps) {
  const open = new Map();
  let asked = null;
  let results = [];
  for (const step of steps) {
    if (step.call) {
      open.set(step.call, step.name);
    } else if (step.result) {
      if (!open.has(step.result)) throw new Refused(`a result for ${step.result}, which nobody called`);
      results.push(readResult(open.get(step.result), step.content, step.failed));
      open.delete(step.result);
    } else {
      if (open.size) throw new Refused(`no result for ${[...open.keys()].join(", ")}`);
      if (step.asked !== undefined) [asked, results] = [step.asked, []];
    }
  }
  if (open.size) throw new Refused(`no result for ${[...open.keys()].join(", ")}`);
  if (asked === null) throw new Refused("nobody asked anything");
  return { asked, results };
}

// ---- writing an answer -------------------------------------------------------

const halves = (text) => [text.slice(0, Math.ceil(text.length / 2)), text.slice(Math.ceil(text.length / 2))];

/** The events of one answer. A held answer stops halfway and stays open. */
const writers = {
  messages({ thinking, text, calls = [], hold }) {
    const events = [{ type: "message_start", message: { content: [], stop_reason: null, usage: { input_tokens: 20, output_tokens: 1 } } }, { type: "ping" }];
    let index = 0;
    const block = (start, deltas) => {
      events.push({ type: "content_block_start", index, content_block: start });
      for (const delta of deltas) events.push({ type: "content_block_delta", index, delta });
      events.push({ type: "content_block_stop", index: index++ });
    };
    if (thinking) {
      const signature = `signature-${++answers}`;
      signed.set(signature, thinking);
      block({ type: "thinking", thinking: "", signature: "" }, [
        ...halves(thinking).map((part) => ({ type: "thinking_delta", thinking: part })), { type: "signature_delta", signature },
      ]);
    }
    if (text) block({ type: "text", text: "" }, halves(text).map((part) => ({ type: "text_delta", text: part })));
    if (hold) return events.slice(0, -1);
    for (const [name, input] of calls) {
      block({ type: "tool_use", id: `toolu_${++answers}`, name, input: {} },
        halves(JSON.stringify(input)).map((part) => ({ type: "input_json_delta", partial_json: part })));
    }
    const stop_reason = calls.length ? "tool_use" : "end_turn";
    return [...events, { type: "message_delta", delta: { stop_reason }, usage: { output_tokens: 9 } }, { type: "message_stop" }];
  },
  responses({ thinking, text, calls = [], hold }) {
    const events = [{ type: "response.created", response: { status: "in_progress" } }];
    const output = [];
    const item = (value, deltas = []) => {
      const output_index = output.length;
      events.push({ type: "response.output_item.added", output_index, item: { type: value.type } });
      for (const [type, delta] of deltas) events.push({ type, output_index, delta });
      events.push({ type: "response.output_item.done", output_index, item: value });
      output.push(value);
    };
    const id = ++answers;
    if (thinking) {
      item({ type: "reasoning", id: `rs_${id}`, summary: [{ type: "summary_text", text: thinking }], encrypted_content: `sealed-${id}` },
        halves(thinking).map((part) => ["response.reasoning_summary_text.delta", part]));
    }
    if (text) {
      item({ type: "message", id: `msg_${id}`, role: "assistant", status: "completed", content: [{ type: "output_text", text, annotations: [] }] },
        halves(text).map((part) => ["response.output_text.delta", part]));
    }
    if (hold) return events.slice(0, -1);
    calls.forEach(([name, input], place) => item({
      type: "function_call", id: `fc_${id}_${place}`, call_id: `call_${id}_${place}`, name, arguments: JSON.stringify(input), status: "completed",
    }));
    return [...events, { type: "response.completed", response: { status: "completed", output, usage: { input_tokens: 20, output_tokens: 9 } } }];
  },
  chat({ thinking, text, calls = [], hold }) {
    const frame = (delta, finish_reason = null) => ({ choices: [{ index: 0, delta, finish_reason }] });
    const events = [frame({ role: "assistant", content: "" })];
    if (thinking) events.push(...halves(thinking).map((reasoning) => frame({ reasoning })));
    if (text) events.push(...halves(text).map((content) => frame({ content })));
    if (hold) return events;
    calls.forEach(([name, input], index) => {
      const [start, end] = halves(JSON.stringify(input));
      events.push(frame({ tool_calls: [{ index, id: `call_${++answers}`, type: "function", function: { name, arguments: start } }] }));
      events.push(frame({ tool_calls: [{ index, function: { arguments: end } }] }));
    });
    events.push(frame({}, calls.length ? "tool_calls" : "stop"));
    return [...events, { choices: [], usage: { prompt_tokens: 20, completion_tokens: 9 } }];
  },
};

// ---- the server --------------------------------------------------------------

const formats = [["/messages", "messages"], ["/responses", "responses"], ["/chat/completions", "chat"]];

const json = (res, status, body) => {
  res.writeHead(status, { "content-type": "application/json" });
  res.end(JSON.stringify(body));
};

/** Answers a request to /ai/<service>/…; `path` is what comes after /ai/. */
export function answer(req, res, path, body) {
  const [service, ...rest] = path.split("/");
  const place = `/${rest.join("/")}`;
  const format = formats.find(([end]) => place.endsWith(end))?.[1];
  const chat = format && JSON.parse(body);
  const entry = { service, path: place, headers: req.headers, body: chat, refused: null, closed: false };
  log.push(entry);
  const key = req.headers["x-api-key"] ?? req.headers.authorization?.replace(/^Bearer /, "") ?? null;
  if (key !== (keys[service] ?? null)) return json(res, 401, { error: { type: "authentication_error", message: "invalid x-api-key" } });
  if (place.endsWith("/models")) return json(res, 200, { data: lists[service] });
  if (!format) return json(res, 404, { error: { message: `no route for ${path}` } });
  if (failures.length) return json(res, failures.shift(), { error: { type: "overloaded_error", message: "Overloaded" } });
  let turn;
  try {
    const { asked, results } = readChat(readers[format](chat));
    turn = think(asked, results);
  } catch (error) {
    if (!(error instanceof Refused)) throw error;
    entry.refused = error.message;
    return json(res, 400, { error: { type: "invalid_request_error", message: error.message } });
  }
  res.writeHead(200, { "content-type": "text/event-stream", "cache-control": "no-cache" });
  for (const event of writers[format](turn)) {
    res.write(format === "chat" ? `data: ${JSON.stringify(event)}\n\n` : `event: ${event.type}\ndata: ${JSON.stringify(event)}\n\n`);
  }
  if (turn.hold) return res.on("close", () => (entry.closed = true));
  res.end(format === "chat" ? "data: [DONE]\n\n" : "");
}

/** What the suite can see and set at /__ai. */
export function control(url) {
  if (url.searchParams.has("fail")) {
    failures = Array(Number(url.searchParams.get("times") ?? 1)).fill(Number(url.searchParams.get("fail")));
  }
  return log;
}
