// What the containers talk to instead of a model's server. They run other people's code, so a server here listens only where
// a container reaches it, under a path that nobody can guess, and gives nothing away.
import { execFileSync } from "node:child_process";
import { randomUUID } from "node:crypto";
import { createServer } from "node:http";

/** Where `host` finds this machine: Docker Desktop leads there from inside, on Linux it's the bridge's address. */
function place(host) {
  if (process.platform !== "linux" || host === "127.0.0.1") return "127.0.0.1";
  const format = "{{(index .IPAM.Config 0).Gateway}}";
  return execFileSync("docker", ["network", "inspect", "bridge", "--format", format], { encoding: "utf8" }).trim();
}

/** Serves `answer(path, body, response)`: the URL for whoever calls this machine `host`, and a way to stop it. */
function serve(host, answer) {
  const secret = `/${randomUUID()}/v1`;
  const server = createServer(async (request, response) => {
    try {
      let body = "";
      for await (const part of request) body += part;
      if (request.url.startsWith(`${secret}/`)) await answer(request.url.slice(secret.length), body, response);
      else response.writeHead(404).end();
    } catch (error) {
      if (!response.headersSent) response.writeHead(400);
      response.end(String(error));
    }
  });
  const url = () => `http://${host}:${server.address().port}${secret}`;
  return new Promise((ready) => server.listen(0, place(host), () => ready({ url: url(), close: () => server.close() })));
}

/**
 * A stand-in for a model: it does what the order's goal says, word for word, and costs nothing. The goal ends with a line
 * `DO [{"tool": "edit_file", "args": {…}}, …]`: one call a turn, then `finish`. With no such line it finishes at once, so
 * the job is nothing but its checks.
 */
export function standin(host) {
  return serve(host, (path, body, response) => {
    const send = (value) => {
      response.setHeader("content-type", "application/json");
      response.end(JSON.stringify(value));
    };
    if (path === "/models") return send({ data: [{ id: "standin", context_length: 131072 }] });
    const { messages = [], tools = [] } = JSON.parse(body);
    const text = messages.map((m) => (typeof m.content === "string" ? m.content : JSON.stringify(m.content))).join("\n");
    // `ork init` and the doctor ask for a call of a tool of theirs.
    const offered = tools.map((tool) => tool.function?.name);
    const steps = JSON.parse(/^DO (\[.*\])$/m.exec(text)?.[1] ?? "[]");
    const done = messages.filter((m) => m.role === "assistant").length;
    const step = offered.includes("finish")
      ? (steps[done] ?? { tool: "finish", args: { summary: "Done." } })
      : { tool: offered[0], args: {} };
    const call = { id: `c${done}`, type: "function", function: { name: step.tool, arguments: JSON.stringify(step.args) } };
    send({
      id: "x",
      model: "standin",
      choices: [{ index: 0, finish_reason: "tool_calls", message: { role: "assistant", content: null, tool_calls: [call] } }],
      usage: { prompt_tokens: 1, completion_tokens: 1 },
    });
  });
}

// What a request may say. Nothing that names another model, a plugin or a route: whoever finds the URL gets this model only.
const ASKED = ["messages", "tools", "tool_choice", "temperature", "top_p", "stop", "reasoning"];
// More than one request can cost: held back while it's out, and taken when the answer doesn't say what it did cost.
const AT_MOST = 0.05;

/**
 * OpenRouter with one model and with the key put in here, so that no container ever has it. Nothing goes out that could take
 * it over `limit` dollars.
 */
export async function keyholder(host, key, model, limit) {
  const headers = { authorization: `Bearer ${key}`, "content-type": "application/json" };
  let spent = 0;
  const server = await serve(host, async (path, body, response) => {
    if (path !== "/models" && path !== "/chat/completions") return response.writeHead(404).end();
    let asked = {};
    if (path === "/chat/completions") {
      if (spent + AT_MOST > limit) return response.writeHead(402).end("the trial's limit is reached");
      // Text and an order's own tools, and no more of it than `AT_MOST` pays for: nothing that the provider runs or fetches.
      const given = JSON.parse(body);
      const plain = given.messages?.every((message) => typeof (message.content ?? "") === "string");
      const ours = (given.tools ?? []).every((tool) => tool.type === "function");
      if (body.length > 400_000 || !plain || !ours) return response.writeHead(400).end("not a request of ork's");
      const taken = Object.fromEntries(ASKED.filter((name) => name in given).map((name) => [name, given[name]]));
      const max_tokens = Math.min(Number(given.max_tokens) || 8_192, 16_384);
      asked = { method: "POST", body: JSON.stringify({ ...taken, model, max_tokens }) };
      spent += AT_MOST;
    }
    const answer = await fetch(`https://openrouter.ai/api/v1${path}`, { headers, ...asked });
    const text = await answer.text();
    const cost = asked.method && answer.ok ? JSON.parse(text).usage?.cost : undefined;
    if (typeof cost === "number") spent += cost - AT_MOST;
    response.writeHead(answer.status, { "content-type": answer.headers.get("content-type") ?? "application/json" });
    response.end(text);
  });
  return { ...server, spent: () => spent };
}
