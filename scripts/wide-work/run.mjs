// The number on wide work (docs/dogfood/v1.0.md, T08): one session of it.
//
//   node scripts/wide-work/run.mjs alone|subagents|ork CHECKOUT [SESSION]
//
// The work: tests for twelve modules of usememos/memos (MIT) that no test names, chosen by a rule before the first run: the
// largest .ts modules under web/src with logic of their own, no hooks. Each session gets a checkout of its own:
//
//   git clone https://github.com/usememos/memos && cd memos && git checkout d45e355dfd0b7c292b8e25dfdbf005816b562613
//   git config core.autocrlf false      on Windows, before the checkout: its linter wants LF
//   (cd web && pnpm install --frozen-lockfile)
//   echo '@AGENTS.md' > CLAUDE.md       for ork, what `ork init --agent claude` writes comes after it
//   git add -A && git commit -m 'Notes for Claude Code'
//
// It's an ordinary headless Claude Code session on your own plan: same model, effort and words for all three, the project's
// settings only, permissions in auto mode, and what would need a person is refused. For ork, ORK_BIN is the folder with the
// binary to measure, and your ORK_CONFIG goes along. With SESSION, one that was stopped from outside goes on.
//
// Then: node scripts/chief-cost.mjs ~/.claude/projects/…/SESSION.jsonl, and scripts/wide-work/mistakes.mjs for the tests.
import { spawn } from 'node:child_process';
import { delimiter, join } from 'node:path';
import { existsSync } from 'node:fs';
import { modules } from './modules.mjs';

const [arm, checkout, session] = process.argv.slice(2);
const work = `These twelve modules of the web app (web/) have no tests of their own:

${modules.map((module) => `- ${module}`).join('\n')}

Give each one a test file in web/tests/, in the style of the tests that are there. Test what the module does, edge cases included, so that a mistake in it makes a test fail. Change nothing under web/src: if you find a bug there, leave it and list it in PR.md.

You're done when \`pnpm lint\` and \`pnpm test\` pass in web/, the work is committed on a new branch \`tests\`, and PR.md in the root of the repo, not committed, has the text of a pull request. Don't push. Nobody is there to answer questions, so decide for yourself.
`;
const windows = `
This is a Windows machine, where four of the project's tests fail before you start: three in tests/type-roles.test.ts and one in tests/icon-sizes.test.ts, which compare paths written with /. Leave those as they are; everything else has to pass.
`;
const how = {
  alone: '',
  subagents: '\nHave the tests written by your own subagents on a cheaper model, and check what they hand in.\n',
  ork: '\nHave the tests written with ork, and check what it hands in.\n',
};
if (!(arm in how) || !checkout) {
  console.error('usage: node scripts/wide-work/run.mjs alone|subagents|ork CHECKOUT [SESSION]');
  process.exit(1);
}

const program = process.platform === 'win32' ? 'ork.exe' : 'ork';
const name = Object.keys(process.env).find((key) => key.toUpperCase() === 'PATH');
const env = { ...process.env };
// The other two don't have ork at all.
const path = env[name].split(delimiter).filter((dir) => dir && !existsSync(join(dir, program)));
const servers = {};
if (arm === 'ork') {
  const bin = process.env.ORK_BIN;
  if (!bin) throw new Error('ORK_BIN: the folder with the ork to measure');
  path.unshift(bin);
  servers.ork = { command: join(bin, program), args: ['mcp'] };
}
env[name] = path.join(delimiter);

const started = Date.now();
const child = spawn(
  'claude',
  [
    '-p',
    ...['--model', 'claude-opus-5-6', '--effort', 'high'],
    ...['--setting-sources', 'project,local'],
    ...['--strict-mcp-config', '--mcp-config', JSON.stringify({ mcpServers: servers })],
    ...['--permission-mode', 'auto', '--permission-prompts', 'none'],
    ...['--output-format', 'json'],
    ...(session ? ['--resume', session] : []),
  ],
  { cwd: checkout, env, stdio: ['pipe', 'pipe', 'inherit'] },
);
const again =
  'You were stopped in the middle, your subagents too. The files are as you left them. Carry on from there.\n';
child.stdin.end(session ? again : work + (process.platform === 'win32' ? windows : '') + how[arm]);
let said = '';
child.stdout.on('data', (chunk) => (said += chunk));
child.on('close', (code) => {
  console.log(`${arm}: exit ${code}, ${((Date.now() - started) / 60000).toFixed(1)} min`);
  console.log(said);
});
