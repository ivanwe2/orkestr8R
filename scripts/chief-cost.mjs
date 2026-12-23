// What a stretch of a Claude Code session cost the chief: the measure behind v0.9's first mark.
//
//   node scripts/chief-cost.mjs SESSION.jsonl 2026-12-23T01:12 2026-12-23T01:50
//
// SESSION.jsonl is the session's transcript (~/.claude/projects/<project>/<session>.jsonl), the times are
// UTC. Subagents aren't counted. The agents' own tokens are in `ork plan status ID --json`.
import { createReadStream } from 'node:fs';
import { createInterface } from 'node:readline';

// Claude Opus 5.6's list prices, dollars per million tokens (2026-12-23), with the one-hour cache.
const PRICE = { wrote: 20, tookIn: 8, reread: 0.2 };

const [file, from, to] = process.argv.slice(2);
if (!to) {
  console.error('usage: node scripts/chief-cost.mjs SESSION.jsonl FROM TO');
  process.exit(1);
}

// One reply is several lines with the same id, each with the reply's usage so far.
const replies = new Map();
for await (const line of createInterface({ input: createReadStream(file) })) {
  let entry;
  try {
    entry = JSON.parse(line);
  } catch {
    continue; // a line cut off while the session is still being written
  }
  const usage = entry.message?.usage;
  if (entry.type !== 'assistant' || entry.isSidechain || !usage) continue;
  if (entry.timestamp < from || entry.timestamp >= to) continue;
  const reply = replies.get(entry.message.id) ?? { wrote: 0, tookIn: 0, reread: 0 };
  reply.wrote = Math.max(reply.wrote, usage.output_tokens ?? 0);
  reply.tookIn = Math.max(
    reply.tookIn,
    (usage.input_tokens ?? 0) + (usage.cache_creation_input_tokens ?? 0),
  );
  reply.reread = Math.max(reply.reread, usage.cache_read_input_tokens ?? 0);
  replies.set(entry.message.id, reply);
}

let total = 0;
const steps = [...replies.values()];
for (const [name, label] of [['wrote', 'wrote'], ['tookIn', 'took in'], ['reread', 'read again']]) {
  const tokens = steps.reduce((sum, step) => sum + step[name], 0);
  const cost = (tokens / 1e6) * PRICE[name];
  total += cost;
  console.log(`${label.padEnd(11)} ${String(tokens).padStart(10)} tokens  $${cost.toFixed(2)}`);
}
console.log(`${String(steps.length).padStart(3)} steps, $${total.toFixed(2)} at list prices`);
