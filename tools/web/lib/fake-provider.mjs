// A scripted, offline model service for the web replay: the Responses API's SSE shape, and a model list.
//
// Nothing here talks to a model: every POST /v1/responses is answered from a fixed script so both backends see
// exactly the same bytes. A request whose text carries SLOW is answered slowly, which is what lets the interrupt
// case stop a real turn in flight.

import { createServer } from "node:http";
import { setTimeout as sleep } from "node:timers/promises";

const REPLY = "Fixture reply: the page drew this answer.";

const MODELS = [
  { id: "fake-model", object: "model", name: "Fake Model" },
  { id: "fake-model-mini", object: "model", name: "Fake Model Mini" },
];

const USAGE = {
  input_tokens: 120,
  input_tokens_details: { cached_tokens: 0 },
  output_tokens: 9,
  output_tokens_details: { reasoning_tokens: 0 },
  total_tokens: 129,
};

function sse(events) {
  let out = "";
  for (const [name, payload] of events) out += `event: ${name}\ndata: ${JSON.stringify(payload)}\n\n`;
  return Buffer.from(out, "utf8");
}

function textEvents(text, { firstChunk = text, rest = "" } = {}) {
  const events = [
    ["response.created", { type: "response.created", response: { id: "resp_fake", status: "in_progress" } }],
    ["response.in_progress", { type: "response.in_progress", response: { id: "resp_fake", status: "in_progress" } }],
    ["response.output_item.added", { type: "response.output_item.added", output_index: 0,
      item: { type: "message", role: "assistant", id: "msg_fake", content: [] } }],
    ["response.content_part.added", { type: "response.content_part.added", item_id: "msg_fake",
      output_index: 0, content_index: 0, part: { type: "output_text", text: "", annotations: [] } }],
    ["response.output_text.delta", { type: "response.output_text.delta", item_id: "msg_fake",
      output_index: 0, content_index: 0, delta: firstChunk }],
  ];
  if (rest) {
    events.push(["response.output_text.delta", { type: "response.output_text.delta", item_id: "msg_fake",
      output_index: 0, content_index: 0, delta: rest }]);
  }
  events.push(
    ["response.output_text.done", { type: "response.output_text.done", item_id: "msg_fake",
      output_index: 0, content_index: 0, text }],
    ["response.content_part.done", { type: "response.content_part.done", item_id: "msg_fake",
      output_index: 0, content_index: 0, part: { type: "output_text", text, annotations: [] } }],
    ["response.output_item.done", { type: "response.output_item.done", output_index: 0,
      item: { type: "message", role: "assistant", id: "msg_fake", status: "completed",
        content: [{ type: "output_text", text, annotations: [] }] } }],
    ["response.completed", { type: "response.completed", response: {
      id: "resp_fake", object: "response", status: "completed", model: "fake-model", output: [],
      usage: USAGE } }],
  );
  return events;
}

function requestText(body) {
  const input = body?.input ?? body?.messages ?? [];
  const asText = (value) => (typeof value === "string" ? value : JSON.stringify(value));
  return asText(input);
}

export async function startFakeProvider() {
  const requests = [];
  const server = createServer(async (req, res) => {
    const url = new URL(req.url, "http://127.0.0.1");
    if (req.method === "GET" && /\/models$/.test(url.pathname)) {
      const body = Buffer.from(JSON.stringify({ object: "list", data: MODELS }), "utf8");
      res.writeHead(200, {
        "Content-Type": "application/json",
        "Content-Length": body.length,
        "Cache-Control": "no-store",
      });
      res.end(body);
      requests.push({ method: "GET", path: url.pathname, status: 200 });
      return;
    }
    if (req.method === "POST" && /\/responses$/.test(url.pathname)) {
      const chunks = [];
      for await (const chunk of req) chunks.push(chunk);
      let body = {};
      try { body = JSON.parse(Buffer.concat(chunks).toString("utf8") || "{}"); } catch { /* scripted anyway */ }
      const slow = requestText(body).includes("SLOW");
      requests.push({ method: "POST", path: url.pathname, slow, model: body.model ?? null });
      if (slow) {
        // The first few events look like any other stream; the rest arrives late enough to interrupt by hand.
        const events = textEvents(REPLY, { firstChunk: "Fixture ", rest: "reply" });
        res.writeHead(200, { "Content-Type": "text/event-stream", "Cache-Control": "no-cache" });
        res.write(sse(events.slice(0, 5)));
        await sleep(6000);
        try {
          if (!res.writableEnded) res.end(sse(events.slice(5)));
        } catch { /* the page or the runtime hung up: that is what an interrupt is */ }
        return;
      }
      const bodyBytes = sse(textEvents(REPLY));
      res.writeHead(200, {
        "Content-Type": "text/event-stream",
        "Cache-Control": "no-cache",
        "Content-Length": bodyBytes.length,
      });
      res.end(bodyBytes);
      return;
    }
    if (req.method === "POST" && /\/chat\/completions$/.test(url.pathname)) {
      const chunks = [];
      for await (const chunk of req) chunks.push(chunk);
      requests.push({ method: "POST", path: url.pathname });
      const delta = { choices: [{ index: 0, delta: { role: "assistant", content: REPLY } }] };
      const done = { choices: [{ index: 0, delta: {}, finish_reason: "stop" }],
        usage: { prompt_tokens: 120, completion_tokens: 9, total_tokens: 129 } };
      const text = `data: ${JSON.stringify(delta)}\n\ndata: ${JSON.stringify(done)}\n\ndata: [DONE]\n\n`;
      const bytes = Buffer.from(text, "utf8");
      res.writeHead(200, { "Content-Type": "text/event-stream", "Cache-Control": "no-cache",
        "Content-Length": bytes.length });
      res.end(bytes);
      return;
    }
    res.writeHead(404, { "Content-Type": "application/json" });
    res.end(JSON.stringify({ error: { message: "not scripted" } }));
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const port = server.address().port;
  return {
    url: `http://127.0.0.1:${port}/v1`,
    port,
    requests,
    async stop() {
      await new Promise((resolve) => server.close(resolve));
    },
  };
}
