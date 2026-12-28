// How many small mistakes in the twelve modules do a session's tests notice? 165 of them, the same for everyone.
//
//   node scripts/wide-work/mistakes.mjs CHECKOUT      (about ten minutes)
//
// Each is put into its module in CHECKOUT, the tests that the session added for it are run, and it's taken out again. So use a
// checkout nobody is working in. One at a time: some of the modules import each other. ork's own check of the same kind
// (`covers`, src/mistakes.rs) has other rules and picks other places, so neither is the other's word for it.
import { execFileSync, spawn } from 'node:child_process';
import { readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { modules } from './modules.mjs';

const START = 'd45e355dfd0b7c292b8e25dfdbf005816b562613';
const PER_MODULE = 14;
const [checkout] = process.argv.slice(2);
if (!checkout) {
  console.error('usage: node scripts/wide-work/mistakes.mjs CHECKOUT');
  process.exit(1);
}
const git = (...args) => execFileSync('git', ['-C', checkout, ...args], { encoding: 'utf8' });

// What to look for, and what it becomes.
const RULES = [
  [/===/g, () => '!=='],
  [/!==/g, () => '==='],
  [/&&/g, () => '||'],
  [/\|\|/g, () => '&&'],
  [/(?<=[\w)\]] )<(?= [\w(])/g, () => '<='],
  [/(?<=[\w)\]] )>(?= [\w(])/g, () => '>='],
  [/<=/g, () => '<'],
  [/>=(?!>)/g, () => '>'],
  [/(?<=[\w)\]] )\+(?= [\w(])/g, () => '-'],
  [/(?<=[\w)\]] )-(?= [\w(])/g, () => '+'],
  [/\btrue\b/g, () => 'false'],
  [/\bfalse\b/g, () => 'true'],
  [/(?<![\w.#$-])\d+(?![\w.%])/g, (number) => String(Number(number) + 1)],
  [/(?<=[( ])!(?=[\w(])/g, () => ''],
  [/\?\?/g, () => '&&'],
  [/"(?=[a-z])[a-z][\w /-]*"/g, () => '"changed"'],
  [/return (?=[\w([{"`!])[^;\n]*;/g, () => 'return undefined as never;'],
];

// Comments, imports and types can't go wrong at run time: blank, with everything else where it was.
const code = (text) => {
  const blank = (part) => part.replace(/[^\n]/g, ' ');
  let inType = false;
  const lines = text.replace(/\/\*[\s\S]*?\*\//g, blank).split('\n');
  return lines
    .map((whole) => {
      const line = whole.replace(/(^|\s)\/\/.*$/, blank);
      if (/^import |^export \* |^\} from |^\s*\| "/.test(line)) return blank(line);
      if (/^(export )?(interface|type) /.test(line)) inType = !/;\s*$/.test(line) || /\{\s*$/.test(line);
      const out = inType || /^(export )?type /.test(line) ? blank(line) : line;
      if (inType && /^\}|;\s*$/.test(line) && !/^\s+/.test(line)) inType = false;
      return out;
    })
    .join('\n');
};

// Chosen by chance, but the same every time.
const choose = (text, seed) => {
  const next = () => (seed = (seed * 1103515245 + 12345) % 2147483648) / 2147483648;
  const clean = code(text);
  const places = RULES.flatMap(([look, becomes]) =>
    [...clean.matchAll(look)].map((hit) => ({ at: hit.index, was: hit[0], now: becomes(hit[0]) })),
  );
  const mixed = places.map((place) => [next(), place]).sort((a, b) => a[0] - b[0]);
  return mixed.slice(0, PER_MODULE).map(([, place]) => place);
};

const web = join(checkout, 'web');
const added = git('diff', '--name-only', START, 'HEAD', '--', 'web/tests').trim().split('\n');
const testsOf = (module) => {
  const path = `@/${module.slice(4).replace(/\.ts$/, '')}`;
  // Through its folder too: "@/…/state" for state/reducer.ts.
  const names = [`"${path}"`, `from "${path.replace(/\/[^/]+$/, '')}"`];
  return added
    .filter((file) => /\.test\.tsx?$/.test(file))
    .map((file) => file.replace(/^web\//, ''))
    .filter((file) => names.some((name) => readFileSync(join(web, file), 'utf8').includes(name)));
};
// vitest's cache of modules can hand out the code of the run before.
const pass = (tests) =>
  new Promise((done) => {
    const args = [join(web, 'node_modules/vitest/vitest.mjs'), 'run', '--fsModuleCache=false', ...tests];
    const child = spawn(process.execPath, args, { cwd: web, stdio: 'ignore' });
    const slow = setTimeout(() => child.kill(), 60000);
    child.on('close', (exit) => {
      clearTimeout(slow);
      done(exit === 0);
    });
  });

let [noticed, all] = [0, 0];
for (const [n, module] of modules.entries()) {
  const file = join(web, module);
  const text = readFileSync(file, 'utf8');
  if (text !== git('show', `${START}:web/${module}`)) throw new Error(`${module} isn't as it was at the start`);
  const tests = testsOf(module);
  const mistakes = choose(text, 1000 + n);
  all += mistakes.length;
  if (!tests.length || !(await pass(tests))) {
    console.log(module.padEnd(64), tests.length ? 'its tests fail' : 'no tests');
    continue;
  }
  let hits = 0;
  for (const { at, was, now } of mistakes) {
    writeFileSync(file, text.slice(0, at) + now + text.slice(at + was.length));
    try {
      if (!(await pass(tests))) hits += 1;
    } finally {
      writeFileSync(file, text);
    }
  }
  if (!(await pass(tests))) throw new Error(`${module}: the tests fail on the untouched code now`);
  noticed += hits;
  console.log(module.padEnd(64), `${hits}/${mistakes.length}`);
}
console.log(`noticed ${noticed} of ${all}`);
