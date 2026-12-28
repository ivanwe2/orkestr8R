// Where a project is tried: a container of its own, or the machine itself.
import { spawn } from "node:child_process";
import { copyFileSync, existsSync, mkdirSync } from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, join } from "node:path";

export const last = (text, lines = 3) => text.trim().split("\n").slice(-lines).join(" / ").slice(0, 300);

/** Runs a program: its output and exit code, never an exception. */
export function run(program, args, { env, cwd, input, minutes = 20 } = {}) {
  return new Promise((done) => {
    const child = spawn(program, args, { cwd, env: { ...process.env, ...env } });
    let out = "";
    child.stdout.on("data", (part) => (out += part));
    child.stderr.on("data", (part) => (out += part));
    child.stdin.on("error", () => {});
    child.stdin.end(input ?? "");
    const timer = setTimeout(() => child.kill(), minutes * 60_000);
    child.on("error", (error) => done({ code: -1, out: String(error) }));
    child.on("close", (code) => {
      clearTimeout(timer);
      done({ code: code ?? -1, out });
    });
  });
}

class Place {
  constructor(project, options) {
    this.project = project;
    this.options = options;
  }

  sh(line, more) {
    return this.exec([this.shell, "-c", line], more);
  }

  /** The same, for what has to work before anything can be tried. */
  async must(what, line, more) {
    const done = await this.sh(line, more);
    if (done.code !== 0) throw new Error(`${what}: ${last(done.out)}`);
    return done.out;
  }
}

/** A container, as a normal user. */
export class Container extends Place {
  shell = "sh";
  home = "/home/dev";
  dir = "/home/dev/project";
  // By its whole path: a project's own environment comes first on the PATH.
  ork = "/usr/local/bin/ork";
  config = "/home/dev/.config/orkestr8r";
  tmp = "/tmp";
  /** How the servers of servers.mjs are called in there. */
  static host = "host.docker.internal";

  get name() {
    return `ork-stranger-${this.project.name}`;
  }

  /** Whether it's a new one, with nothing of the project in it. */
  async start() {
    if (this.options.keep && (await run("docker", ["start", this.name])).code === 0) return false;
    await run("docker", ["rm", "-f", "-v", this.name]);
    const settings = ["--name", this.name, "--label", "ork.strangers=1", "--add-host", `${Container.host}:host-gateway`];
    const made = await run("docker", ["run", "-d", ...settings, "--entrypoint", "sleep", this.project.image, "infinity"]);
    if (made.code !== 0) throw new Error(`no container: ${last(made.out)}`);
    const tools = `(${this.project.root}) >/tmp/root.log 2>&1 || { tail -3 /tmp/root.log; exit 1; }`;
    await this.must("its tools", tools, { root: true });
    await this.must("a user", "useradd -m dev 2>/dev/null || adduser -D dev", { root: true });
    // As everybody has it: tests commit in repositories of their own (changesets').
    const git = "git config --global user.name dev && git config --global user.email dev@localhost";
    await this.must("a name for git", git, { cwd: this.home });
    return true;
  }

  async bring(ork) {
    const copied = await run("docker", ["cp", ork, `${this.name}:${this.ork}`]);
    if (copied.code !== 0) throw new Error(copied.out);
    await this.must("ork", `chmod 755 ${this.ork} && ${this.ork} --version`, { root: true });
  }

  /** `argv` as the normal user in the checkout, or as root. */
  exec(argv, { root = false, cwd = root ? "/" : this.dir, env = {}, input, minutes } = {}) {
    const vars = Object.keys(env).flatMap((name) => ["-e", name]);
    const active = this.project.venv && !root;
    // As `activate` does it.
    const venv = `${this.dir}/.venv`;
    const within = active ? ["sh", "-c", `PATH=${venv}/bin:$PATH VIRTUAL_ENV=${venv} exec "$@"`, "sh"] : [];
    const args = ["exec", "-i", "-u", root ? "root" : "dev", "-w", cwd, ...vars, this.name, ...within, ...argv];
    return run("docker", args, { env, input, minutes });
  }

  end() {
    return run("docker", this.options.keep ? ["stop", "-t", "1", this.name] : ["rm", "-f", "-v", this.name]);
  }
}

const windows = process.platform === "win32";

/** This machine: how it is on Windows and macOS, which containers say nothing about. For one that can be thrown away. */
export class Machine extends Place {
  shell = windows ? "C:/Program Files/Git/bin/sh.exe" : "sh";
  static host = "127.0.0.1";

  constructor(project, options) {
    super(project, options);
    const base = join(process.env.RUNNER_TEMP ?? tmpdir(), "strangers", project.name).replaceAll("\\", "/");
    mkdirSync(base, { recursive: true });
    this.home = base;
    this.dir = `${base}/project`;
    this.ork = `${base}/${windows ? "ork.exe" : "ork"}`;
    this.config = `${base}/config/orkestr8r`;
    this.tmp = base;
  }

  async start() {
    return !existsSync(this.dir);
  }

  async bring(ork) {
    copyFileSync(ork, this.ork);
  }

  /** The install lines are written for Linux. */
  sh(line, more) {
    return super.sh(windows ? line.replaceAll(".venv/bin/", ".venv/Scripts/") : line, more);
  }

  exec(argv, { cwd = this.dir, env = {}, input, minutes } = {}) {
    // ork's own settings, not the ones of whoever runs this.
    const own = { XDG_CONFIG_HOME: `${this.home}/config`, APPDATA: `${this.home}/config`, ORK_STATE_DIR: `${this.home}/state` };
    const vars = { ...env, ...(argv[0] === this.ork ? own : {}) };
    if (this.project.venv) {
      const venv = join(this.dir, ".venv");
      vars.VIRTUAL_ENV = venv;
      const path = Object.keys(process.env).find((name) => name.toUpperCase() === "PATH") ?? "PATH";
      vars[path] = join(venv, windows ? "Scripts" : "bin") + delimiter + process.env[path];
    }
    return run(argv[0], argv.slice(1), { cwd, env: vars, input, minutes });
  }

  async end() {}
}
