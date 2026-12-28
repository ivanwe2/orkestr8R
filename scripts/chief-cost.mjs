// What a Claude Code session cost, or a stretch of it, its subagents included: the measure behind ork's numbers.
//
//   node scripts/chief-cost.mjs SESSION.jsonl [2026-12-23T01:12 2026-12-23T01:50]
//
// SESSION.jsonl is the session's transcript (~/.claude/projects/<project>/<session>.jsonl); its subagents' are in the folder
// of the same name. The times are UTC. What ork's own models cost is in `ork plan report ID`.
import { existsSync, readdirSync, readFileSync } from 'node:fs';

// Anthropic's list prices on 2026-12-28, dollars per million tokens: input, kept for 5 minutes, kept for an hour, read again,
// output. Haiku 5.5 costs five times that for a prompt over 100,000 tokens.
const PRICES = [
  [/^claude-opus-5-[56]/, [4, 5, 8, 0.2, 20]],
  [/^claude-sonnet-5-[56]/, [2, 2.5, 4, 0.1, 10]],
  [/^claude-haiku-5-5/, [0.1, 0.125, 0.2, 0.01, 0.5]],
];
const priceOf = (model, tokens) => {
  const found = PRICES.find(([name]) => name.test(model));
  if (!found) throw new Error(`no price for ${model}: add it to PRICES`);
  const prompt = tokens[0] + tokens[1] + tokens[2] + tokens[3];
  const times = model.startsWith('claude-haiku') && prompt > 100_000 ? 5 : 1;
  return found[1].map((price) => price * times);
};

const [main, from = '', to = '9'] = process.argv.slice(2);
if (!main) {
  console.error('usage: node scripts/chief-cost.mjs SESSION.jsonl [FROM TO]');
  process.exit(1);
}
const folder = `${main.replace(/\.jsonl$/, '')}/subagents`;
const subagents = existsSync(folder) ? readdirSync(folder).filter((file) => file.endsWith('.jsonl')) : [];

// One reply is several lines with the same id, each with the reply's usage so far.
const replies = new Map();
let [first, last] = ['9', ''];
for (const file of [main, ...subagents.map((name) => `${folder}/${name}`)]) {
  for (const line of readFileSync(file, 'utf8').split('\n')) {
    let entry;
    try {
      entry = JSON.parse(line);
    } catch {
      continue; // a line cut off while the session is still being written
    }
    const { timestamp, message } = entry;
    if (!timestamp || timestamp < from || timestamp >= to) continue;
    if (timestamp < first) first = timestamp;
    if (timestamp > last) last = timestamp;
    const usage = message?.usage;
    if (entry.type !== 'assistant' || !usage || message.model === '<synthetic>') continue;
    const who = file === main ? 'chief' : 'subagents';
    const reply = replies.get(message.id) ?? { who, model: message.model, at: timestamp, tokens: [0, 0, 0, 0, 0] };
    const hour = usage.cache_creation?.ephemeral_1h_input_tokens ?? 0;
    const now = [
      usage.input_tokens ?? 0,
      (usage.cache_creation_input_tokens ?? 0) - hour,
      hour,
      usage.cache_read_input_tokens ?? 0,
      usage.output_tokens ?? 0,
    ];
    reply.tokens = reply.tokens.map((count, i) => Math.max(count, now[i]));
    replies.set(message.id, reply);
  }
}

// What a whole session's first request finds in the cache, another session left there. It's counted as new, or whichever was
// measured last would look cheaper.
if (!from) {
  const chief = [...replies.values()].filter((reply) => reply.who === 'chief');
  const opening = chief.sort((a, b) => (a.at < b.at ? -1 : 1))[0];
  if (opening) {
    opening.tokens[2] += opening.tokens[3];
    opening.tokens[3] = 0;
  }
}

const sums = new Map();
for (const { who, model, tokens } of replies.values()) {
  const key = `${who} (${model})`;
  const sum = sums.get(key) ?? { steps: 0, wrote: 0, tookIn: 0, reread: 0, dollars: 0 };
  const price = priceOf(model, tokens);
  sum.steps += 1;
  sum.wrote += tokens[4];
  sum.tookIn += tokens[0] + tokens[1] + tokens[2];
  sum.reread += tokens[3];
  sum.dollars += tokens.reduce((all, count, i) => all + (count * price[i]) / 1e6, 0);
  sums.set(key, sum);
}
let total = 0;
for (const [key, { steps, wrote, tookIn, reread, dollars }] of sums) {
  total += dollars;
  console.log(`${key}: ${steps} steps, wrote ${wrote}, took in ${tookIn}, read again ${reread}: $${dollars.toFixed(2)}`);
}
const minutes = (Date.parse(last) - Date.parse(first)) / 60_000;
console.log(`${minutes.toFixed(1)} minutes, $${total.toFixed(2)} at list prices`);
