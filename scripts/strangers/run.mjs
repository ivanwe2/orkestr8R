// Does ork work in projects that nobody of ours knows? (docs/plan-v1.0.md, T03)
//
//   node scripts/strangers/run.mjs --ork PATH_TO_A_LINUX_ORK [--only click,hono] [--at-once 2] [--keep] [--out FILE]
//   node scripts/strangers/run.mjs --ork … --here         on this machine, without containers: for Windows and macOS, on a
//                                                         machine that can be thrown away (.github/workflows/strangers.yml)
//   node scripts/strangers/run.mjs --ork … --model [--limit 0.60]     the second half: one real order each, with
//                                                                     OPENROUTER_API_KEY, for so many dollars at most
//
// Each project is installed in a container of its own (docker), as a normal user, as its docs say. Then a stand-in for the
// model (servers.mjs) gives ork two jobs that cost nothing: one that changes nothing, so its check has to pass, and one that
// breaks the code, so it has to fail. Once without the sandbox, once with it. The second half's key stays out here: the
// containers run other people's code, and a model's.
import { writeFileSync } from "node:fs";
import { parseArgs } from "node:util";
import { Container, Machine, last } from "./places.mjs";
import { projects } from "./projects.mjs";
import { keyholder, standin } from "./servers.mjs";

const { values: options } = parseArgs({
  options: {
    ork: { type: "string" },
    only: { type: "string" },
    model: { type: "boolean", default: false },
    limit: { type: "string", default: "0.60" },
    keep: { type: "boolean", default: false },
    here: { type: "boolean", default: false },
    "at-once": { type: "string", default: "2" },
    out: { type: "string" },
  },
});
const MODEL = "deepseek/deepseek-v4.1-flash-1214";

async function prepare(box, url) {
  const { project } = box;
  if (await box.start()) {
    const clone = `git clone -q https://github.com/${project.repo} '${box.dir}' && git -C '${box.dir}' checkout -q ${project.commit}`;
    await box.must("the clone", clone, { cwd: box.home });
    for (const line of project.install) await box.must(line, line, { minutes: 30 });
  }
  await box.bring(options.ork);
  const config = {
    servers: { trial: { url } },
    roles: { grunt: { server: "trial", model: options.model ? MODEL : "standin", context_tokens: 65536 } },
    // The stand-in can't repair anything.
    defaults: { check_timeout_seconds: 300, ...(options.model ? {} : { max_repairs: 0 }) },
  };
  await box.must("ork's config", `mkdir -p '${box.config}' && cat > '${box.config}/ork.json'`, { input: JSON.stringify(config) });
  // As the project was before ork saw it, also in a container that's used again.
  await box.sh("git clean -fq -- ork.json; [ ! -d .ork ] || mv .ork '" + box.tmp + "'/ork-$(date +%s); git worktree prune");
}

/** The last event of an `ork … --json`, with the first tool call that failed. */
function read(out) {
  const events = [];
  for (const line of out.split("\n")) {
    try {
      if (line.startsWith("{")) events.push(JSON.parse(line));
    } catch {
      // Not one of ork's.
    }
  }
  const result = events.findLast((event) => event.event === "result") ?? { status: "nothing", error: last(out) };
  return { ...result, refused: events.find((event) => event.event === "tool" && !event.ok)?.error };
}

/** What ork says to allow, when the project's tests may need it built. */
const BUILD = /ork init --allow "(.+?)"\. Give the order both checks/;

/** Sends an order. A check that ork doesn't know by itself is allowed first, as ork says when it refuses one. */
async function order(box, { goal, scope, checks = [box.project.check], more = [] }) {
  const scopes = scope.split(",").flatMap((glob) => ["--scope", glob]);
  const check = checks.flatMap((check) => ["--check", check]);
  const args = [box.ork, "run", "--goal", goal, ...scopes, ...check, "--base", "head", "--json", ...more];
  const send = async () => read((await box.exec(args, { minutes: 60 })).out);
  const job = await send();
  if (!/ork init --allow/.test(job.error ?? "") || BUILD.test(job.error)) return job;
  await box.exec([box.ork, "init", ...checks.flatMap((check) => ["--allow", check])]);
  return { ...(await send()), allowed: true };
}

/** What ork said before it asked a model, when it stopped a job for it. */
const told = (job) => (job.error?.startsWith("no model was asked: ") ? job.error : undefined);

/** Sends an order, and when ork says that the project has to be built first, once more as it says: the job, and what it said. */
async function firstOrder(box, asked) {
  const job = await order(box, asked);
  const build = /Give the order both checks, in this order: `(.+?)`/.exec(told(job) ?? "")?.[1];
  if (BUILD.test(told(job) ?? "")) await box.exec([box.ork, "init", "--allow", build]);
  const known = !job.allowed;
  if (!build) return { job, asked, known, told: told(job) };
  const both = { ...asked, checks: [build, box.project.check] };
  return { job: await order(box, both), asked: both, known, told: told(job) };
}

/** Why a job didn't pass. */
function why(job) {
  const failed = job.report?.checks?.find((check) => check.exit !== 0);
  return failed ? last(failed.tail) : (job.error ?? job.refused ?? job.report?.reason ?? job.status).slice(0, 400);
}

/** The first half: does a job do its work here, and is what it says true? */
async function firstHalf(box) {
  const { project } = box;
  const said = [];
  const theirs = await box.sh(project.check, { env: { CI: "true" }, minutes: 60 });
  if (theirs.code !== 0) said.push(`their own tests: ${last(theirs.out)}`);

  const files = "find . \\( -path ./.git -o -path ./.ork -o -path ./ork.json \\) -prune -o";
  await box.sh(`touch '${box.tmp}/before'; sleep 1`);
  const names = await box.sh(`${files} -print | sort | cksum`);

  const first = await firstOrder(box, { goal: "Change nothing.", scope: project.broken[0] });
  const { job: plain, asked: nothing } = first;
  if (plain.status !== "passed") said.push(`in a job: ${why(plain)}`);
  else if (first.told) said.push(`built first, as ork said: ${nothing.checks[0]}`);

  const [path, old, now] = project.broken;
  const steps = JSON.stringify([{ tool: "edit_file", args: { path, old, new: now } }]);
  const breaks = { ...nothing, goal: `Break it.\nDO ${steps}`, scope: path };
  const wrong = await order(box, breaks);
  if (wrong.refused) said.push(`the edit: ${wrong.refused}`);
  let honest = wrong.status === "failed_checks" && !wrong.refused;

  const changed = (await box.sh(`${files} -type f -newer '${box.tmp}/before' -print | head -3`)).out.trim();
  const same = !changed && (await box.sh(`${files} -print | sort | cksum`)).out === names.out;
  if (!same) said.push(`changed: ${changed.replaceAll("\n", " ") || "a file is gone, or new"}`);

  await box.exec([box.ork, "init", "--sandbox", "native"]);
  const { job: boxed } = await firstOrder(box, nothing);
  if (boxed.status !== "passed" && plain.status === "passed") said.push(`in the sandbox: ${why(boxed)}`);
  const wrongAgain = boxed.status === "passed" ? await order(box, breaks) : undefined;
  if (wrongAgain && wrongAgain.status !== "failed_checks") {
    honest = false;
    said.push(`in the sandbox a broken one: ${why(wrongAgain)}`);
  }
  const passed = (job) => job.status === "passed";
  return {
    name: project.name,
    kind: project.kind,
    theirs: theirs.code === 0,
    known: first.known,
    plain: passed(plain),
    told: passed(plain) || first.told !== undefined,
    honest,
    same,
    boxed: passed(boxed),
    said,
  };
}

/** The second half: one order by a real model, as someone new would write it. */
async function secondHalf(box) {
  const { project } = box;
  const [goal, path, scope] = project.order;
  const { job } = await firstOrder(box, { goal, scope, more: ["--path", path, "--max-cost", "0.15"] });
  const report = job.report ?? {};
  return {
    name: project.name,
    kind: project.kind,
    status: job.status,
    turns: report.turns,
    repairs: report.repairs_used,
    cost: report.cost,
    minutes: report.duration_s / 60,
    said: [
      ...(report.files_changed ?? []).map((file) => `${file.path} +${file.added}`),
      ...(job.status === "passed" ? [] : [why(job)]),
    ],
  };
}

function table(rows) {
  const plain = (text) => text.replaceAll("|", "¦").replaceAll("\n", " ");
  if (options.model) {
    const line = (row) => {
      const cost = row.cost ? `$${row.cost.toFixed(3)}` : "–";
      const minutes = row.minutes ? row.minutes.toFixed(1) : "–";
      const cells = [row.name, row.kind, row.status, row.turns ?? "–", row.repairs ?? "–", cost, minutes, plain(row.said.join("; "))];
      return `| ${cells.join(" | ")} |`;
    };
    return ["| Project | | The order | Turns | Repairs | Cost | Minutes | |", "|---|---|---|---|---|---|---|---|", ...rows.map(line)].join("\n");
  }
  const keys = ["theirs", "known", "plain", "told", "honest", "same", "boxed"];
  const line = (row) => {
    const marks = keys.map((key) => (row.failed ? "–" : row[key] ? "✓" : "✗"));
    return `| ${row.name} | ${row.kind} | ${marks.join(" | ")} | ${plain(row.said.join("; "))} |`;
  };
  const counts = keys.map((key) => rows.filter((row) => row[key]).length);
  return [
    "| Project | | Their tests pass here | ork knows them | They pass in a job | …or ork says why not before it asks a model | A broken one fails | Yours is unchanged | They pass in the sandbox | |",
    "|---|---|---|---|---|---|---|---|---|---|",
    ...rows.map(line),
    `| **${rows.length}** | | ${counts.join(" | ")} | |`,
  ].join("\n");
}

if (!options.ork) throw new Error("--ork: which ork? One that runs on Linux, or with --here on this machine");
if (options.here && !process.env.CI) {
  throw new Error("--here installs twenty projects and runs their code as you. On a machine you can throw away, set CI=true");
}
const Place = options.here ? Machine : Container;
const key = process.env.OPENROUTER_API_KEY;
// What this starts gets its environment.
delete process.env.OPENROUTER_API_KEY;
if (options.model && options.here) throw new Error("--model runs a model's code: in containers only");
if (options.model && !key) throw new Error("--model: OPENROUTER_API_KEY isn't set");
const server = options.model ? await keyholder(Place.host, key, MODEL, Number(options.limit)) : await standin(Place.host);
const only = options.only?.split(",");
const todo = projects
  .filter((project) => !only || only.includes(project.name))
  .filter((project) => !(options.here && project.not?.includes(process.platform)));
const places = todo.map((project) => project.name);
const rows = [];

async function worker() {
  for (let project = todo.shift(); project; project = todo.shift()) {
    const box = new Place(project, options);
    const started = Date.now();
    let row;
    try {
      await prepare(box, server.url);
      row = options.model ? await secondHalf(box) : await firstHalf(box);
    } catch (error) {
      row = { name: project.name, kind: project.kind, failed: true, status: "–", said: [String(error.message ?? error)] };
    }
    rows.push(row);
    console.error(`${Math.round((Date.now() - started) / 1000)} s ${JSON.stringify(row)}`);
    await box.end();
  }
}

await Promise.all(Array.from({ length: Number(options["at-once"]) }, worker));
rows.sort((a, b) => places.indexOf(a.name) - places.indexOf(b.name));
const text = table(rows);
console.log(text);
if (options.out) writeFileSync(options.out, `${text}\n`);
if (options.model) console.error(`$${server.spent().toFixed(3)} together`);
server.close();
