// Does ork work in projects that nobody of ours knows? (docs/plan-v1.0.md, T03)
//
//   node scripts/strangers/run.mjs --ork PATH_TO_A_LINUX_ORK [--only click,hono] [--at-once 2] [--keep] [--out FILE]
//   node scripts/strangers/run.mjs --ork … --model [--limit 0.60]     the second half: one real order each, with
//                                                                     OPENROUTER_API_KEY, for so many dollars at most
//
// Each project is installed in a container of its own (docker), as a normal user, as its docs say. Then a stand-in for the
// model (servers.mjs) gives ork two jobs that cost nothing: one that changes nothing, so its check has to pass, and one that
// breaks the code, so it has to fail. Once without the sandbox, once with it. The second half's key stays out here: the
// containers run other people's code, and a model's.
import { spawn } from "node:child_process";
import { writeFileSync } from "node:fs";
import { parseArgs } from "node:util";
import { projects } from "./projects.mjs";
import { keyholder, standin } from "./servers.mjs";

const { values: options } = parseArgs({
  options: {
    ork: { type: "string" },
    only: { type: "string" },
    model: { type: "boolean", default: false },
    limit: { type: "string", default: "0.60" },
    keep: { type: "boolean", default: false },
    "at-once": { type: "string", default: "2" },
    out: { type: "string" },
  },
});
const MODEL = "deepseek/deepseek-v4.1-flash-1214";
const HOME = "/home/dev";
const PROJECT = "/home/dev/project";
// By its whole path: a project's own environment comes first on the PATH.
const ORK = "/usr/local/bin/ork";
const CONFIG = `${HOME}/.config/orkestr8r`;

/** Runs a program: its output and exit code, never an exception. */
function run(program, args, { env, input, minutes = 20 } = {}) {
  return new Promise((done) => {
    const child = spawn(program, args, { env: { ...process.env, ...env } });
    let out = "";
    child.stdout.on("data", (part) => (out += part));
    child.stderr.on("data", (part) => (out += part));
    child.stdin.end(input ?? "");
    const timer = setTimeout(() => child.kill(), minutes * 60_000);
    child.on("error", (error) => done({ code: -1, out: String(error) }));
    child.on("close", (code) => {
      clearTimeout(timer);
      done({ code: code ?? -1, out });
    });
  });
}

const last = (text, lines = 3) => text.trim().split("\n").slice(-lines).join(" / ").slice(0, 300);

/** A project's container. */
class Box {
  constructor(project) {
    this.project = project;
    this.name = `ork-stranger-${project.name}`;
  }

  /** Whether it's a new one. */
  async start() {
    if (options.keep && (await run("docker", ["start", this.name])).code === 0) return false;
    await run("docker", ["rm", "-f", "-v", this.name]);
    const settings = ["--name", this.name, "--label", "ork.strangers=1", "--add-host", "host.docker.internal:host-gateway"];
    const made = await run("docker", ["run", "-d", ...settings, "--entrypoint", "sleep", this.project.image, "infinity"]);
    if (made.code !== 0) throw new Error(`no container: ${last(made.out)}`);
    return true;
  }

  /** `argv` as the normal user in the checkout, or as root. */
  exec(argv, { root = false, cwd = root ? "/" : PROJECT, env = {}, input, minutes } = {}) {
    const vars = Object.keys(env).flatMap((name) => ["-e", name]);
    const active = this.project.venv && !root;
    // As `activate` does it.
    const within = active ? ["sh", "-c", `PATH=${PROJECT}/.venv/bin:$PATH VIRTUAL_ENV=${PROJECT}/.venv exec "$@"`, "sh"] : [];
    const args = ["exec", "-i", "-u", root ? "root" : "dev", "-w", cwd, ...vars, this.name, ...within, ...argv];
    return run("docker", args, { env, input, minutes });
  }

  sh(line, more) {
    return this.exec(["sh", "-c", line], more);
  }

  /** The same, for what has to work before anything can be tried. */
  async must(what, line, more) {
    const done = await this.sh(line, more);
    if (done.code !== 0) throw new Error(`${what}: ${last(done.out)}`);
    return done.out;
  }
}

async function prepare(box, url) {
  const { project } = box;
  if (await box.start()) {
    await box.must("its tools", `(${project.root}) >/tmp/root.log 2>&1 || { tail -3 /tmp/root.log; exit 1; }`, { root: true });
    await box.must("a user", "useradd -m dev 2>/dev/null || adduser -D dev", { root: true });
    const git = "git config --global user.name dev && git config --global user.email dev@localhost";
    const clone = `git clone -q https://github.com/${project.repo} ${PROJECT} && git -C ${PROJECT} checkout -q ${project.commit}`;
    await box.must("the clone", `${git} && ${clone}`, { cwd: HOME });
    for (const line of project.install) await box.must(line, line);
  }
  const copied = await run("docker", ["cp", options.ork, `${box.name}:${ORK}`]);
  if (copied.code !== 0) throw new Error(copied.out);
  await box.must("ork", `chmod 755 ${ORK} && ${ORK} --version`, { root: true });
  const config = {
    servers: { trial: { url } },
    roles: { grunt: { server: "trial", model: options.model ? MODEL : "standin", context_tokens: 65536 } },
    // The stand-in can't repair anything.
    defaults: { check_timeout_seconds: 300, ...(options.model ? {} : { max_repairs: 0 }) },
  };
  await box.must("ork's config", `mkdir -p ${CONFIG} && cat > ${CONFIG}/ork.json`, { input: JSON.stringify(config) });
  // As the project was before ork saw it, also in a container that's used again.
  await box.sh("git clean -fq -- ork.json; [ ! -d .ork ] || mv .ork /tmp/ork-$(date +%s); git worktree prune");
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
  const args = [ORK, "run", "--goal", goal, ...scopes, ...check, "--base", "head", "--json", ...more];
  const send = async () => read((await box.exec(args, { minutes: 60 })).out);
  const job = await send();
  if (!/ork init --allow/.test(job.error ?? "") || BUILD.test(job.error)) return job;
  await box.exec([ORK, "init", ...checks.flatMap((check) => ["--allow", check])]);
  return { ...(await send()), allowed: true };
}

/** What ork said before it asked a model, when it stopped a job for it. */
const told = (job) => (job.error?.startsWith("no model was asked: ") ? job.error : undefined);

/** Sends an order, and when ork says that the project has to be built first, once more as it says: the job, and what it said. */
async function firstOrder(box, asked) {
  const job = await order(box, asked);
  const build = /Give the order both checks, in this order: `(.+?)`/.exec(told(job) ?? "")?.[1];
  if (BUILD.test(told(job) ?? "")) await box.exec([ORK, "init", "--allow", build]);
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
  await box.sh("touch /tmp/before; sleep 1");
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

  const changed = (await box.sh(`${files} -type f -newer /tmp/before -print | head -3`)).out.trim();
  const same = !changed && (await box.sh(`${files} -print | sort | cksum`)).out === names.out;
  if (!same) said.push(`changed: ${changed.replaceAll("\n", " ") || "a file is gone, or new"}`);

  await box.exec([ORK, "init", "--sandbox", "native"]);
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

if (!options.ork) throw new Error("--ork: which ork? One that runs on Linux");
const key = process.env.OPENROUTER_API_KEY;
if (options.model && !key) throw new Error("--model: OPENROUTER_API_KEY isn't set");
const server = options.model ? await keyholder(key, MODEL, Number(options.limit)) : await standin();
const only = options.only?.split(",");
const todo = projects.filter((project) => !only || only.includes(project.name));
const places = todo.map((project) => project.name);
const rows = [];

async function worker() {
  for (let project = todo.shift(); project; project = todo.shift()) {
    const box = new Box(project);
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
    await run("docker", options.keep ? ["stop", "-t", "1", box.name] : ["rm", "-f", "-v", box.name]);
  }
}

await Promise.all(Array.from({ length: Number(options["at-once"]) }, worker));
rows.sort((a, b) => places.indexOf(a.name) - places.indexOf(b.name));
const text = table(rows);
console.log(text);
if (options.out) writeFileSync(options.out, `${text}\n`);
if (options.model) console.error(`$${server.spent().toFixed(3)} together`);
server.close();
