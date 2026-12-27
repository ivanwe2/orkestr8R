// Writes assets/licences.txt: the licences of the projects that are in the `ork` program, which most of them ask to come along
// with it. `ork license` prints the file. Run it when a test says that a package is missing there (tests/it/licences.rs), in the
// image that has both cargo and node (scripts/sandbox.Dockerfile):
//
//   docker run --rm -v "$PWD:/work" -w /work -v orkestr8r-cargo-registry:/usr/local/cargo/registry \
//     -v orkestr8r-rustup:/usr/local/rustup ork-dev node scripts/licences.mjs
//
// Which packages: what Cargo.lock has for every system, as far as `ork` is made of it, and what the war room's page is made of. The
// ones that only build or test are named at the end. Names without versions: a licence hardly ever changes with one.
import { execFileSync } from "node:child_process";
import { existsSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const OUT = "assets/licences.txt";
const PAGE = ["react", "react-dom", "scheduler"];

const run = (args) => JSON.parse(execFileSync("cargo", args, { encoding: "utf8", maxBuffer: 1 << 28 }));
const meta = run(["metadata", "--format-version", "1", "--locked"]);
const packages = new Map(meta.packages.map((p) => [p.id, p]));
const nodes = new Map(meta.resolve.nodes.map((n) => [n.id, n]));

const inside = new Set();
const walk = (id) => {
  if (inside.has(id)) return;
  inside.add(id);
  for (const dep of nodes.get(id).deps) if (dep.dep_kinds.some((kind) => kind.kind === null)) walk(dep.pkg);
};
walk(meta.resolve.root);
inside.delete(meta.resolve.root);

const found = [...inside].map((id) => {
  const p = packages.get(id);
  const dir = p.manifest_path.replace(/[\\/]Cargo\.toml$/, "");
  return { name: p.name, licence: p.license ?? "", authors: p.authors, dir };
});
for (const name of PAGE) {
  const dir = [join("web/node_modules", name), join("/node_modules", name)].find(existsSync);
  if (!dir) throw new Error(`${name}: run npm ci in web first`);
  const { license } = JSON.parse(readFileSync(join(dir, "package.json"), "utf8"));
  found.push({ name: `${name} (npm)`, licence: license, authors: [], dir });
}

// One choice is enough where a package offers several, and MIT is the shortest. Where all of them hold, all come along. A NOTICE
// always does: the Apache licence says so.
const ORDER = [/mit/i, /isc/i, /zlib/i, /bsd|bsl|boost/i, /unlicense/i, /apache/i];
function textsOf(p) {
  const files = readdirSync(p.dir).filter((name) => /^(licen[cs]e|copying|unlicense|notice|copyright)/i.test(name) && !/\.(rs|html|tmpl)$/i.test(name));
  const notices = files.filter((name) => /^notice/i.test(name));
  let texts = files.filter((name) => !notices.includes(name) && /\w/.test(name));
  const choice = !/\bAND\b/.test(p.licence);
  if (choice && texts.length > 1) {
    const best = ORDER.map((kind) => texts.find((name) => kind.test(name.replace(/^licen[cs]e/i, "")))).find(Boolean);
    texts = [best ?? texts[0]];
  }
  const read = (name) => {
    try {
      return readFileSync(join(p.dir, name), "utf8");
    } catch {
      return ""; // a folder
    }
  };
  const all = [...texts, ...notices].map(read).filter((text) => text.trim());
  return all.length ? all : [standard(p)];
}

const APACHE = (() => {
  const other = found.find((p) => existsSync(join(p.dir, "LICENSE-APACHE")));
  return readFileSync(join(other.dir, "LICENSE-APACHE"), "utf8");
})();

// A few packages name a licence and don't have its text.
function standard({ name, licence, authors }) {
  const who = authors.map((author) => author.replace(/\s*<.*>/, "")).join(", ") || `the authors of ${name}`;
  if (/\bMIT\b/.test(licence)) return MIT.replace("WHO", who);
  if (/Apache-2\.0/.test(licence)) return `Copyright ${who}\n\n${APACHE}`;
  throw new Error(`${name}: no text for ${licence}`);
}

const MIT = `Copyright (c) WHO

Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated documentation files (the
"Software"), to deal in the Software without restriction, including without limitation the rights to use, copy, modify, merge, publish,
distribute, sublicense, and/or sell copies of the Software, and to permit persons to whom the Software is furnished to do so, subject to
the following conditions:

The above copyright notice and this permission notice shall be included in all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY
CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE
SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
`;

// The same words once, whoever has them. What differs is mostly who holds the copyright: those lines are taken out from the top
// and kept with the package's name.
const texts = new Map();
for (const p of found) {
  for (const text of textsOf(p)) {
    const lines = text.replace(/\r\n?/g, "\n").replace(/[ \t]+$/gm, "").trim().split("\n");
    const isHolder = (line, i) => i < 12 && /^\s*(copyright|\(c\)|©)/i.test(line);
    const holders = lines.filter(isHolder).map((line) => line.trim());
    const clean = lines.filter((line, i) => !isHolder(line, i)).join("\n").replace(/\n{3,}/g, "\n\n").trim();
    const title = /^(the )?(mit|isc|zlib|bsd)[^\n]*licen[cs]e[^\n]*\n/i;
    const key = clean.replace(title, "").toLowerCase().replace(/[^a-z0-9]+/g, " ").trim();
    const entry = texts.get(key) ?? { names: new Set(), holders: new Map(), text: clean };
    entry.names.add(p.name);
    for (const holder of holders) entry.holders.set(holder, (entry.holders.get(holder) ?? new Set()).add(p.name));
    texts.set(key, entry);
  }
}

const sorted = (names) => [...names].sort((a, b) => (a < b ? -1 : a > b ? 1 : 0));
const entries = [...texts.values()].map(({ names, holders, text }) => {
  const whose = [...holders].map(([holder, of]) => `${holder} (${sorted(of).join(", ")})`);
  return { names: sorted(names), text: [sorted(whose).join("\n"), text].filter(Boolean).join("\n\n") };
});
entries.sort((a, b) => b.names.length - a.names.length || (a.names[0] < b.names[0] ? -1 : 1));

const kept = new Set(found.map((p) => p.name));
const rest = sorted(new Set(meta.packages.map((p) => p.name).filter((name) => !kept.has(name) && name !== "orkestr8r")));

const line = "=".repeat(100);
const wrap = (names) => {
  const lines = [""];
  for (const [i, name] of names.entries()) {
    const word = i < names.length - 1 ? `${name},` : name;
    const last = lines.at(-1);
    if (last && last.length + word.length + 1 > 100) lines.push(word);
    else lines[lines.length - 1] = last ? `${last} ${word}` : word;
  }
  return lines.join("\n");
};
const out = [
  "ork is made with the work of many others. These are their licences, each with the packages it's for.\nMade by scripts/licences.mjs.",
  ...entries.map(({ names, text }) => `${line}\n${wrap(names)}\n${line}\n\n${text}`),
  `${line}\nOnly for building and testing ork, and not in it:\n${line}\n\n${wrap(rest)}`,
];
writeFileSync(OUT, out.join("\n\n") + "\n");
console.log(`${OUT}: ${kept.size} packages, ${entries.length} texts, ${Math.round(out.join("").length / 1024)} KB`);
